// @vitest-environment jsdom
// Which corpus a door carries: documents only, and from a memory or a session
// the way back to the document corpus used last (#33).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { saveLastKb } from "../api/prefs";
import { setLastGalleryUrl } from "../lib/lastGalleryUrl";
import type { CorpusRow } from "../lib/corpora";
import { useActiveKb } from "./useActiveKb";
import { useDocumentKb, useNavKb } from "./useDocumentKb";

const LIST: CorpusRow[] = [
  { name: "memory-alpha", kind: "memory", memory_scope: "project" },
  { name: "notes", kind: "documents" },
  { name: "papers", kind: "documents" },
  { name: "sessions", kind: "sessions", memory_scope: "global" },
];
const h = vi.hoisted(() => ({ kbs: undefined as unknown }));
vi.mock("./useKbs", () => ({ useKbs: () => ({ data: h.kbs }) }));

function Probe() {
  return <output data-testid="kb">{`${useNavKb()}|${useDocumentKb()}|${useActiveKb()}`}</output>;
}
/** `nav|document|active` at an address. */
function at(url: string): string {
  render(
    <MemoryRouter initialEntries={[url]}>
      <Probe />
    </MemoryRouter>,
  );
  const text = screen.getByTestId("kb").textContent!;
  cleanup();
  return text;
}

beforeEach(() => {
  h.kbs = LIST;
  window.localStorage.clear();
  setLastGalleryUrl("/", null);
});
afterEach(cleanup);

describe("useNavKb and useDocumentKb", () => {
  it("carry the corpus in the address when it holds documents", () => {
    expect(at("/a/papers/x.html")).toBe("papers|papers|papers");
    expect(at("/search?kb=papers")).toBe("papers|papers|papers");
  });

  it("an unscoped document page stays without a corpus, even with one remembered", () => {
    saveLastKb("papers");
    expect(at("/")).toBe("null|notes|notes");
  });

  it("from a memory, a session or their pages, go back to this tab's last document corpus", () => {
    setLastGalleryUrl("/?kb=papers", "papers");
    saveLastKb("notes");
    expect(at("/a/memory-alpha/x.html")).toBe("papers|papers|memory-alpha");
    expect(at("/search?kb=sessions")).toBe("papers|papers|sessions");
    expect(at("/memory")).toBe("papers|papers|notes");
    expect(at("/sessions/s1")).toBe("papers|papers|notes");
    expect(at("/day")).toBe("papers|papers|notes");
  });

  it("a new tab uses the remembered corpus, and so does a tab whose last gallery was a memory corpus", () => {
    saveLastKb("papers");
    expect(at("/a/memory-alpha/x.html")).toBe("papers|papers|memory-alpha");
    setLastGalleryUrl("/?kb=memory-alpha", "memory-alpha");
    expect(at("/memory")).toBe("papers|papers|notes");
  });

  it("adds no corpus to the links when the last one is the default: they lead there anyway", () => {
    setLastGalleryUrl("/", "notes");
    saveLastKb("papers");
    for (const url of ["/memory", "/sessions", "/day"]) expect(at(url)).toBe("null|notes|notes");
    expect(at("/a/memory-alpha/x.html")).toBe("null|notes|memory-alpha");
  });

  it("never leads back to a memory corpus or to one that is gone", () => {
    for (const kb of ["memory-alpha", "gone"]) {
      saveLastKb(kb);
      expect(at("/a/memory-alpha/x.html")).toBe("null|notes|memory-alpha");
    }
  });

  it("keeps the corpus in the address while the list has not loaded", () => {
    h.kbs = undefined;
    saveLastKb("papers");
    expect(at("/a/memory-alpha/x.html")).toBe("memory-alpha|memory-alpha|memory-alpha");
    expect(at("/memory")).toBe("null|null|null");
  });

  it("an install with no document corpus keeps its own", () => {
    h.kbs = LIST.filter((k) => k.kind !== "documents");
    expect(at("/a/sessions/x.html")).toBe("sessions|sessions|sessions");
    expect(at("/")).toBe("null|memory-alpha|memory-alpha");
  });
});
