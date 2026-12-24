// Writes a .br and a .gz copy beside every text or wasm file of <dist>/assets. The daemons send a copy as it
// is to a browser that accepts it, so nobody compresses the same bytes again for each request.
//
// Only assets/: a name there carries a hash of the content, so a copy can never belong to an older file.
// index.html, annotate.js and the other plain names keep their name when they change, and get none.
//
// The last step of `npm run build` in web/ and web-code/. The dev server and the unit tests do not run it.
//
//   node ../ui/scripts/precompress.mjs [dist]
import { readFile, readdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { promisify } from "node:util";
import { brotliCompress, constants, gzip } from "node:zlib";

const ASSETS = join(process.argv[2] ?? "dist", "assets");
const COMPRESSIBLE = /\.(?:js|mjs|css|svg|json|wasm)$/;
/** Below this a file fits in one network packet either way. */
const MIN_BYTES = 1024;
// One below the top level, which takes more than twice as long for 2 % less.
const BROTLI_QUALITY = 10;

const br = promisify(brotliCompress);
const gz = promisify(gzip);

const started = Date.now();
const names = (await readdir(ASSETS)).filter((name) => COMPRESSIBLE.test(name));
const sizes = await Promise.all(
  names.map(async (name) => {
    const file = join(ASSETS, name);
    const raw = await readFile(file);
    if (raw.length < MIN_BYTES) return null;
    const params = {
      [constants.BROTLI_PARAM_QUALITY]: BROTLI_QUALITY,
      [constants.BROTLI_PARAM_SIZE_HINT]: raw.length,
    };
    const [asBr, asGz] = await Promise.all([br(raw, { params }), gz(raw, { level: 9 })]);
    await Promise.all([writeFile(`${file}.br`, asBr), writeFile(`${file}.gz`, asGz)]);
    return [raw.length, asBr.length, asGz.length];
  }),
);

const done = sizes.filter((s) => s !== null);
const kib = (i) => Math.round(done.reduce((sum, s) => sum + s[i], 0) / 1024);
console.log(
  `precompress: ${done.length} files, ${kib(0)} KiB -> ${kib(1)} KiB br, ${kib(2)} KiB gz in ${Date.now() - started} ms`,
);
