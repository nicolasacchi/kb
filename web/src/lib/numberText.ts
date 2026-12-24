// Numbers as en-US text without `Intl`. The first `Intl.NumberFormat` (and the
// first `toLocaleString`) of a page loads the number tables: about 15 ms of
// blocked main thread. A path that runs while a page is opening words its
// numbers here instead. The text is the one `Intl` gives (numberText.test.ts).

/** `1234567.891` as "1,234,567.89": thousands grouped, two decimals at most. For finite numbers. */
export function groupedNumber(n: number): string {
  const [whole = "", decimals] = String(Number(n.toFixed(2))).split(".");
  const text = whole.replace(/\B(?=(\d{3})+$)/g, ",");
  return decimals === undefined ? text : `${text}.${decimals}`;
}

const UNITS = ["", "K", "M", "B", "T"] as const;

/** `12345` as "12.3K": one decimal at most. For finite numbers, 0 or more. */
export function compactNumber(n: number): string {
  let unit = 0;
  let tenths = Math.round(n * 10);
  while (tenths >= 10_000 && unit < UNITS.length - 1) {
    unit += 1;
    // From `n` each time: a value rounded twice can round the wrong way.
    tenths = Math.round((n * 10) / 1000 ** unit);
  }
  return `${tenths / 10}${UNITS[unit]}`;
}
