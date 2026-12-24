// Run: node --test ui/scripts/precompress.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { brotliDecompressSync, gunzipSync } from "node:zlib";

const script = join(dirname(fileURLToPath(import.meta.url)), "precompress.mjs");

test("a hashed script gets both copies; a small file, a font and a file with a plain name get none", () => {
  const dist = mkdtempSync(join(tmpdir(), "precompress-"));
  try {
    const text = "export const a = 1;\n".repeat(200);
    mkdirSync(join(dist, "assets"));
    writeFileSync(join(dist, "assets", "main-abc.js"), text);
    writeFileSync(join(dist, "assets", "tiny-abc.js"), "1;");
    writeFileSync(join(dist, "assets", "font-abc.woff2"), text);
    writeFileSync(join(dist, "index.html"), text);
    writeFileSync(join(dist, "annotate.js"), text);

    execFileSync(process.execPath, [script, dist]);

    assert.deepEqual(readdirSync(join(dist, "assets")).sort(), [
      "font-abc.woff2",
      "main-abc.js",
      "main-abc.js.br",
      "main-abc.js.gz",
      "tiny-abc.js",
    ]);
    assert.deepEqual(readdirSync(dist).sort(), ["annotate.js", "assets", "index.html"]);
    const copy = (ext) => readFileSync(join(dist, "assets", `main-abc.js.${ext}`));
    assert.equal(brotliDecompressSync(copy("br")).toString(), text);
    assert.equal(gunzipSync(copy("gz")).toString(), text);
  } finally {
    rmSync(dist, { recursive: true, force: true });
  }
});
