// BPH A2 — the shared terminal-list goldens and the "hostile wire" variant
// generator. Test-only: imported by `*.test.ts` files, never by the app.
//
// The goldens live in `tests/fixtures/terms-list-v1.json` and are read by the
// Rust wire tests too (`routes/terms.rs`, `terminal/wire.rs`), so neither side
// can drift from the other silently.

// Node's fs without Node typings (same trick as api/sessionCard.test.ts).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};

const here = (rel: string): string => decodeURIComponent(new URL(rel, import.meta.url).pathname);

export type WireRow = Record<string, unknown>;
export interface Golden {
  name: string;
  row: WireRow;
}
export interface Variant {
  label: string;
  row: WireRow;
}

/** The goldens: live, stale, pane_dead and unknown_harness rows, as the daemon sends them. */
export function loadTermsGoldens(): Golden[] {
  // The path goes through a parameter on purpose: Vite rewrites a literal
  // `new URL("<literal>", import.meta.url)` into a `/@fs/...` asset URL, which is not a file path.
  const path = here("../../../tests/fixtures/terms-list-v1.json");
  const doc = JSON.parse(fs.readFileSync(path, "utf8")) as { schema: string; rows: Golden[] };
  if (doc.schema !== "terms-list-v1") throw new Error(`unexpected fixture schema ${doc.schema}`);
  return doc.rows;
}

/**
 * Variants a hostile or newer wire can produce from one golden: each field
 * nulled, all fields but `id` nulled, each field removed (a
 * `skip_serializing_if` field, or a daemon from before the field), and every
 * field replaced by a wrong-typed value. The `id` always stays: a row
 * without one is not a row (the decoder drops it, and that is tested on its
 * own). Some variants are states the daemon never sends (a live row with a null
 * `pane_pid`); the bar is "does not throw", not "renders sensibly".
 */
export function hostileVariants(golden: Golden): Variant[] {
  const keys = Object.keys(golden.row).filter((k) => k !== "id");
  const out: Variant[] = [{ label: `${golden.name}: as sent`, row: { ...golden.row } }];
  for (const k of keys) {
    out.push({ label: `${golden.name}: ${k} null`, row: { ...golden.row, [k]: null } });
    const without = { ...golden.row };
    delete without[k];
    out.push({ label: `${golden.name}: ${k} removed`, row: without });
    out.push({ label: `${golden.name}: ${k} wrong type`, row: { ...golden.row, [k]: { unexpected: true } } });
    out.push({ label: `${golden.name}: ${k} number`, row: { ...golden.row, [k]: 7 } });
  }
  const allNull: WireRow = { id: golden.row.id };
  for (const k of keys) allNull[k] = null;
  out.push({ label: `${golden.name}: all null`, row: allNull });
  out.push({ label: `${golden.name}: id only`, row: { id: golden.row.id } });
  return out;
}
