// The words about who loads the machine: the strip's sentence, a row's figures and when they may change.
import { describe, expect, it } from "vitest";
import type { TermHostLoad } from "../../api/generated/TermHostLoad";
import type { TermLoad } from "../../api/generated/TermLoad";
import type { TermLoadOther } from "../../api/generated/TermLoadOther";
import { formatRate, holdLoad, LOAD_STEP_MS, loadFacts, loadSentence, twoFigures } from "./loadModel";

const MB = 1024 ** 2;
const term = (id: string, o: Partial<TermLoad> = {}): TermLoad => ({ id, cpu_cores: 0, read_bps: 0, write_bps: 0, io_full_avg10: 0, ...o });
const other = (kind: TermLoadOther["kind"], name: string, o: Partial<TermLoadOther> = {}): TermLoadOther => ({
  kind,
  name,
  cpu_cores: 0,
  read_bps: 0,
  write_bps: 0,
  ...o,
});
const load = (o: Partial<TermHostLoad>): TermHostLoad => ({ cpu_avg10: 0, io_avg10: 0, cpu_busy: false, io_busy: false, terms: [], others: [], ...o });
const say = (l: TermHostLoad): string | null => loadSentence(l, (id) => id.toUpperCase());

describe("figures", () => {
  it("have two digits, and next to nothing is nothing", () => {
    expect([0.054, 1, 1.84, 9.96, 45.4, 124, 1000].map(twoFigures)).toEqual(["0.054", "1", "1.8", "10", "45", "120", "1000"]);
    expect(formatRate(45.4 * MB)).toBe("45 MB/s");
    expect(formatRate(1.24 * 1024 * MB)).toBe("1.2 GB/s");
    expect([formatRate(null), formatRate(0), formatRate(0.05 * MB)]).toEqual(["", "", ""]);
  });
});

describe("loadSentence", () => {
  const one = term("a", { cpu_cores: 3.2, read_bps: 45 * MB });

  it("a calm machine and one nobody reports are not spoken of", () => {
    expect(say(load({ terms: [one] }))).toBeNull();
    expect(loadSentence(null, (id) => id)).toBeNull();
  });
  it("one, two and four loaders: three are named", () => {
    expect(say(load({ io_busy: true, terms: [one] }))).toBe("The disks are busy: A reads 45 MB/s.");
    const db = other("container", "postgres", { read_bps: 12 * MB });
    expect(say(load({ io_busy: true, terms: [one], others: [db] }))).toBe("The disks are busy: A reads 45 MB/s, a container (postgres) 12 MB/s.");
    const four = load({ io_busy: true, terms: [term("b", { read_bps: 8 * MB }), one], others: [db, other("own", "", { write_bps: 30 * MB })] });
    expect(say(four)).toBe("The disks are busy: A reads 45 MB/s, other programs of yours write 30 MB/s, a container (postgres) reads 12 MB/s.");
  });
  it("one that does little beside the heaviest is not blamed", () => {
    expect(say(load({ io_busy: true, terms: [one, term("b", { read_bps: 4 * MB })] }))).toBe("The disks are busy: A reads 45 MB/s.");
  });
  it("without rates it says only that the machine is busy", () => {
    const first = term("a", { cpu_cores: null, read_bps: null, write_bps: null });
    expect(say(load({ io_busy: true, terms: [first] }))).toBe("The disks are busy.");
  });
  it("the processor has its own loaders; with both busy the disks' are named", () => {
    const ci = other("service", "ci", { cpu_cores: 1 });
    expect(say(load({ cpu_busy: true, terms: [one], others: [ci] }))).toBe("The processor is busy: A uses 3.2 cores, the service ci 1 core.");
    expect(say(load({ cpu_busy: true, io_busy: true, terms: [one], others: [ci] }))).toBe("The disks and the processor are busy: A reads 45 MB/s.");
  });
});

describe("loadFacts", () => {
  it("one that waits is a victim only when it does not keep the disk busy itself", () => {
    const l = load({ terms: [term("a", { cpu_cores: 1.8, read_bps: 45 * MB, io_full_avg10: 90 }), term("b", { io_full_avg10: 61 }), term("c")] });
    expect(loadFacts(l, "a")).toBe("1.8 cores · reads 45 MB/s");
    expect(loadFacts(l, "b")).toBe("waits for the disk");
    expect(loadFacts(l, "c")).toBeNull();
    expect(loadFacts(l, "gone")).toBeNull();
    expect(loadFacts(null, "a")).toBeNull();
  });
});

describe("holdLoad", () => {
  it("figures change once in a step, a verdict at once", () => {
    const first = holdLoad(null, load({ terms: [term("a")] }), 1_000);
    const next = load({ terms: [term("b")] });
    expect(holdLoad(first, next, 1_000 + LOAD_STEP_MS - 1)).toBe(first);
    expect(holdLoad(first, next, 1_000 + LOAD_STEP_MS).load).toBe(next);
    const busy = load({ io_busy: true });
    expect(holdLoad(first, busy, 1_001).load).toBe(busy);
    expect(holdLoad(first, null, 1_001).load).toBeNull();
  });
});
