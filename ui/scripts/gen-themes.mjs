#!/usr/bin/env node
// V70-A7 — regenerate the checked-in theme artefacts from the registry.
//
//   crates/kb-code-server/themes/registry.json   (the SOURCE, kbc-theme/1)
//        ↓
//   ui/src/themes/registry.gen.ts                (metadata for the picker)
//   ui/src/themes/index.gen.ts                   (which looks there are; every page)
//   ui/src/themes/themes.gen.css                 (one block per theme of kb's own set)
//   ui/src/themes/terminal.gen.ts                (what a terminal needs of each of those)
//   ui/src/themes/looks/*.gen.ts                 (one module per imported family,
//                                                 loaded when it is chosen)
//
// The registry lives in the SERVER crate (same ruling as the command
// registry): the daemon serves it verbatim at `GET /api/themes` via
// `include_str!`, so a CLI/agent caller and the SPA read the same bytes.
// The SPAs must NEVER import from `../crates` at build time — the Docker SPA
// stages only copy their app plus `ui/`, so a build-time reach across the crate
// boundary would work locally and break in the image. Hence: a dev-time
// script writes checked-in artefacts, and `registry.gen.test.ts` regenerates
// them in memory and asserts byte equality so the copies cannot go stale.
//
// Run: `node ui/scripts/gen-themes.mjs` (or `npm run gen:themes` in web-code/).
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { generateIndexTs, generateLooks, generateRegistryTs, generateTerminalTs, generateThemesCss } from "../src/themes/derive.ts";

export const REGISTRY_PATH = fileURLToPath(
  new URL("../../crates/kb-code-server/themes/registry.json", import.meta.url),
);
export const REGISTRY_TS_PATH = fileURLToPath(
  new URL("../src/themes/registry.gen.ts", import.meta.url),
);
export const THEMES_CSS_PATH = fileURLToPath(
  new URL("../src/themes/themes.gen.css", import.meta.url),
);
export const TERMINAL_TS_PATH = fileURLToPath(
  new URL("../src/themes/terminal.gen.ts", import.meta.url),
);

export const INDEX_TS_PATH = fileURLToPath(
  new URL("../src/themes/index.gen.ts", import.meta.url),
);
export const LOOKS_DIR = fileURLToPath(new URL("../src/themes/looks/", import.meta.url));

export function loadRegistry(path = REGISTRY_PATH) {
  return JSON.parse(readFileSync(path, "utf8"));
}

const invokedDirectly =
  process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1];

if (invokedDirectly) {
  const registry = loadRegistry();
  writeFileSync(REGISTRY_TS_PATH, generateRegistryTs(registry));
  writeFileSync(THEMES_CSS_PATH, generateThemesCss(registry));
  writeFileSync(TERMINAL_TS_PATH, generateTerminalTs(registry));
  writeFileSync(INDEX_TS_PATH, generateIndexTs(registry));
  const looks = generateLooks(registry);
  mkdirSync(LOOKS_DIR, { recursive: true });
  // A family that is gone takes its module with it.
  for (const f of readdirSync(LOOKS_DIR)) if (f.endsWith(".gen.ts") && !looks.has(f)) rmSync(LOOKS_DIR + f);
  for (const [file, text] of looks) writeFileSync(LOOKS_DIR + file, text);
  console.log(
    `gen-themes: ${registry.themes.length} themes → registry.gen.ts + index.gen.ts + themes.gen.css + terminal.gen.ts + ${looks.size - 1} families in looks/`,
  );
}
