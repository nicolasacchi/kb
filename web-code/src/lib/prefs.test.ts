import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  clampCodeFontSize,
  CODE_FONT_SIZE_DEFAULT,
  CODE_FONT_SIZE_MAX,
  CODE_FONT_SIZE_MIN,
  coldSeedRepo,
  effectiveDensity,
  loadDensity,
  loadAttentionOverlay,
  loadPresenceOverlay,
  loadCodeFontSize,
  loadDiffSyntaxHighlight,
  loadLastRepo,
  loadPrefs,
  loadWrap,
  saveAttentionOverlay,
  savePresenceOverlay,
  saveCodeFontSize,
  saveDiffSyntaxHighlight,
  saveLastRepo,
  saveWrap,
} from "./prefs";

// vitest runs in the node env here (no DOM), so stub a minimal in-memory
// localStorage for the persistence round-trip — same approach kb's own
// `web/src/api/prefs.test.ts` uses.
function stubLocalStorage() {
  const store: Record<string, string> = {};
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => (k in store ? store[k] : null),
    setItem: (k: string, v: string) => {
      store[k] = v;
    },
    removeItem: (k: string) => {
      delete store[k];
    },
    clear: () => {
      for (const k of Object.keys(store)) delete store[k];
    },
  });
}

describe("coldSeedRepo (cold-entry gating)", () => {
  const REPOS = ["alpha", "beta", "gamma"]; // alpha is the repos[0] default

  it("seeds the remembered repo on a bare cold entry", () => {
    expect(
      coldSeedRepo({ repos: REPOS, explicitRepo: null, pathname: "/", lastRepo: "beta" }),
    ).toBe("beta");
  });

  it("does nothing while the repo list is still loading", () => {
    expect(
      coldSeedRepo({ repos: [], explicitRepo: null, pathname: "/", lastRepo: "beta" }),
    ).toBeNull();
  });

  it("yields to an explicit selection", () => {
    expect(
      coldSeedRepo({ repos: REPOS, explicitRepo: "gamma", pathname: "/", lastRepo: "beta" }),
    ).toBeNull();
  });

  it("only seeds on the bare '/' path", () => {
    expect(
      coldSeedRepo({ repos: REPOS, explicitRepo: null, pathname: "/search", lastRepo: "beta" }),
    ).toBeNull();
    expect(
      coldSeedRepo({ repos: REPOS, explicitRepo: null, pathname: "/r/beta/x.rs", lastRepo: "beta" }),
    ).toBeNull();
  });

  it("no-ops when there is nothing remembered", () => {
    expect(
      coldSeedRepo({ repos: REPOS, explicitRepo: null, pathname: "/", lastRepo: null }),
    ).toBeNull();
  });

  it("no-ops when the remembered repo is already the repos[0] default", () => {
    expect(
      coldSeedRepo({ repos: REPOS, explicitRepo: null, pathname: "/", lastRepo: "alpha" }),
    ).toBeNull();
  });

  it("ghost-repo guard: ignores a remembered repo no longer configured", () => {
    expect(
      coldSeedRepo({ repos: REPOS, explicitRepo: null, pathname: "/", lastRepo: "deleted" }),
    ).toBeNull();
  });
});

describe("lastRepo persistence", () => {
  beforeEach(() => stubLocalStorage());

  it("round-trips through localStorage", () => {
    expect(loadLastRepo()).toBeNull();
    saveLastRepo("beta");
    expect(loadLastRepo()).toBe("beta");
  });

  it("is a no-op write when unchanged (doesn't thrash localStorage)", () => {
    saveLastRepo("beta");
    const before = JSON.stringify(loadPrefs());
    saveLastRepo("beta");
    expect(JSON.stringify(loadPrefs())).toBe(before);
  });

  it("degrades to defaults on corrupt JSON rather than throwing", () => {
    localStorage.setItem("kbc:prefs", "{not json");
    expect(loadLastRepo()).toBeNull();
  });
});

describe("diffSyntaxHighlight pref (V4.D2)", () => {
  beforeEach(() => stubLocalStorage());

  it("defaults ON", () => {
    expect(loadDiffSyntaxHighlight()).toBe(true);
  });

  it("round-trips false", () => {
    saveDiffSyntaxHighlight(false);
    expect(loadDiffSyntaxHighlight()).toBe(false);
    saveDiffSyntaxHighlight(true);
    expect(loadDiffSyntaxHighlight()).toBe(true);
  });
});

describe("attentionOverlay pref (V3.2-B3)", () => {
  beforeEach(() => stubLocalStorage());

  it("defaults OFF", () => {
    expect(loadAttentionOverlay()).toBe(false);
  });

  it("round-trips true", () => {
    saveAttentionOverlay(true);
    expect(loadAttentionOverlay()).toBe(true);
    saveAttentionOverlay(false);
    expect(loadAttentionOverlay()).toBe(false);
  });
});

describe("presenceOverlay pref (OL PRES3)", () => {
  beforeEach(() => stubLocalStorage());

  it("defaults ON", () => {
    expect(loadPresenceOverlay()).toBe(true);
    expect(loadPrefs().presenceOverlay).toBe(true);
  });

  it("round-trips false and true", () => {
    savePresenceOverlay(false);
    expect(loadPresenceOverlay()).toBe(false);
    savePresenceOverlay(true);
    expect(loadPresenceOverlay()).toBe(true);
  });
});

describe("wrap pref (SH.C3)", () => {
  beforeEach(() => stubLocalStorage());

  it("defaults OFF", () => {
    expect(loadWrap()).toBe(false);
  });

  it("round-trips true", () => {
    saveWrap(true);
    expect(loadWrap()).toBe(true);
    saveWrap(false);
    expect(loadWrap()).toBe(false);
  });

  it("is a no-op write when unchanged (doesn't thrash localStorage)", () => {
    saveWrap(true);
    const before = JSON.stringify(loadPrefs());
    saveWrap(true);
    expect(JSON.stringify(loadPrefs())).toBe(before);
  });
});

describe("codeFontSize pref (SH.C3/V80-R2)", () => {
  beforeEach(() => stubLocalStorage());

  it("defaults to CODE_FONT_SIZE_DEFAULT", () => {
    expect(loadCodeFontSize()).toBe(CODE_FONT_SIZE_DEFAULT);
  });

  it("round-trips an in-range value", () => {
    saveCodeFontSize(14);
    expect(loadCodeFontSize()).toBe(14);
  });

  it("clamps below the minimum on save", () => {
    expect(saveCodeFontSize(0)).toBe(CODE_FONT_SIZE_MIN);
    expect(loadCodeFontSize()).toBe(CODE_FONT_SIZE_MIN);
  });

  it("clamps above the maximum on save", () => {
    expect(saveCodeFontSize(99)).toBe(CODE_FONT_SIZE_MAX);
    expect(loadCodeFontSize()).toBe(CODE_FONT_SIZE_MAX);
  });

  it("clampCodeFontSize rounds fractional pixels", () => {
    expect(clampCodeFontSize(13.6)).toBe(14);
  });

  it("clampCodeFontSize degrades non-finite input to the default", () => {
    expect(clampCodeFontSize(Number.NaN)).toBe(CODE_FONT_SIZE_DEFAULT);
    expect(clampCodeFontSize(Number.POSITIVE_INFINITY)).toBe(CODE_FONT_SIZE_DEFAULT);
  });

  it("degrades a corrupt stored value to the default", () => {
    localStorage.setItem("kbc:prefs", JSON.stringify({ codeFontSize: "not-a-number" }));
    expect(loadCodeFontSize()).toBe(CODE_FONT_SIZE_DEFAULT);
  });
});

// PH2-CSHELL - the density default is computed at read time from the phone query and never written.
describe("effectiveDensity (PH2-CSHELL)", () => {
  it("a stored choice always wins, on either viewport", () => {
    expect(effectiveDensity("comfortable", true)).toBe("comfortable");
    expect(effectiveDensity("compact", false)).toBe("compact");
    expect(effectiveDensity("compact", true)).toBe("compact");
    expect(effectiveDensity("comfortable", false)).toBe("comfortable");
  });
  it("with nothing stored: compact on a phone, comfortable elsewhere", () => {
    expect(effectiveDensity(undefined, true)).toBe("compact");
    expect(effectiveDensity(undefined, false)).toBe("comfortable");
  });
});

describe("loadDensity reads the phone query and writes nothing (PH2-CSHELL)", () => {
  beforeEach(() => {
    stubLocalStorage();
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });
  const phone = (matches: boolean) =>
    vi.stubGlobal("window", {
      matchMedia: (q: string) => ({ matches: matches && q === "(max-width: 860px)" }),
      dispatchEvent: () => true,
    });

  it("fresh browser: compact on a phone, comfortable on a desktop, no key stored either way", () => {
    phone(true);
    expect(loadDensity()).toBe("compact");
    phone(false);
    expect(loadDensity()).toBe("comfortable");
    expect(localStorage.getItem("kbc:prefs")).toBeNull();
  });

  it("an unrelated prefs save does not freeze the default into storage", () => {
    phone(true);
    saveLastRepo("alpha");
    expect(JSON.parse(localStorage.getItem("kbc:prefs")!)).not.toHaveProperty("density");
    expect(loadDensity()).toBe("compact");
  });

  it("a stored choice beats the phone default", () => {
    phone(true);
    localStorage.setItem("kbc:prefs", JSON.stringify({ density: "comfortable" }));
    expect(loadDensity()).toBe("comfortable");
  });
});
