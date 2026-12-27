// Who loads the machine, as the strip and a row's details say it: pure functions over the daemon's `load`
// (`GET /api/terms/memory`). Whether it is busy is the runner's word and never decided here; every string is in
// `pauseCopy.ts`.

import type { TermHostLoad } from "../../api/generated/TermHostLoad";
import type { TermLoad } from "../../api/generated/TermLoad";
import type { TermLoadOther } from "../../api/generated/TermLoadOther";
import { pauseCopy } from "./pauseCopy";

const MB = 1024 ** 2;
const copy = pauseCopy.load;

/** Who is named: at most three, each with at least this much and a tenth of what the heaviest has. */
const NAMED = 3;
const DISK_FROM = MB;
const CORES_FROM = 0.5;

/** A terminal that stood waiting for a disk this long (percent of the last 10 s) is said to wait. */
const WAITS_FROM = 20;

/** The figures of the screen change at most this often. */
export const LOAD_STEP_MS = 5_000;

/** Two figures, so that a number does not dance: 124 is "120", 1.84 is "1.8". */
export function twoFigures(n: number): string {
  return Number(n.toPrecision(2)).toString();
}

/** Bytes per second: "45 MB/s", "1.2 GB/s"; "" for next to nothing. */
export function formatRate(bps: number | null): string {
  const mb = (bps ?? 0) / MB;
  if (mb < 0.1) return "";
  return mb >= 1024 ? `${twoFigures(mb / 1024)} GB/s` : `${twoFigures(mb)} MB/s`;
}

type Rates = Pick<TermLoad, "cpu_cores" | "read_bps" | "write_bps">;

const cores = (r: Rates): number => r.cpu_cores ?? 0;
const disk = (r: Rates): number => (r.read_bps ?? 0) + (r.write_bps ?? 0);

/** Those of `all` that make the load, the heaviest first. */
function causes<T extends Rates>(all: readonly T[], amount: (r: Rates) => number, from: number): T[] {
  const most = Math.max(0, ...all.map(amount));
  return all
    .filter((r) => amount(r) >= Math.max(from, most / 10))
    .sort((a, b) => amount(b) - amount(a))
    .slice(0, NAMED);
}

interface Named extends Rates {
  name: string;
  /** "other programs of yours" are many. */
  many: boolean;
}

function otherName(o: TermLoadOther): string {
  if (o.kind === "own") return copy.own;
  return o.kind === "container" ? copy.container(o.name) : copy.service(o.name);
}

/** "A reads 45 MB/s, B 12 MB/s, C writes 3 MB/s": the verb is said again only when it is another one. */
function listed(who: readonly Named[], act: (n: Named) => { verb: (many: boolean) => string; amount: string }): string {
  let said: unknown = null;
  return who
    .map((n) => {
      const { verb, amount } = act(n);
      const again = verb === said;
      said = verb;
      return again ? `${n.name} ${amount}` : `${n.name} ${verb(n.many)} ${amount}`;
    })
    .join(", ");
}

/**
 * The strip's one sentence, or null while the machine is calm or nothing is known. With both busy the disks' loaders are
 * named: everything waits for a disk, also what uses the processor. `nameOf` names a terminal.
 */
export function loadSentence(load: TermHostLoad | null, nameOf: (id: string) => string): string | null {
  if (load === null || !(load.io_busy || load.cpu_busy)) return null;
  const all: Named[] = [
    ...load.terms.map((t) => ({ ...t, name: nameOf(t.id), many: false })),
    ...load.others.map((o) => ({ ...o, name: otherName(o), many: o.kind === "own" })),
  ];
  if (load.io_busy) {
    const who = listed(causes(all, disk, DISK_FROM), (n) => {
      const [read, write] = [n.read_bps ?? 0, n.write_bps ?? 0];
      return read >= write ? { verb: copy.reads, amount: formatRate(read) } : { verb: copy.writes, amount: formatRate(write) };
    });
    return copy.sentence(load.cpu_busy ? copy.both : copy.disks, who);
  }
  const who = listed(causes(all, cores, CORES_FROM), (n) => ({ verb: copy.uses, amount: copy.cores(twoFigures(cores(n))) }));
  return copy.sentence(copy.processor, who);
}

/**
 * What one terminal uses: "1.8 cores · reads 45 MB/s"; null when that is nothing or not known. One of those that keep the
 * disks busy waits for them too, so "waits for the disk" is said of the others alone.
 */
export function loadFacts(load: TermHostLoad | null, id: string): string | null {
  const t = load?.terms.find((x) => x.id === id);
  if (load === null || t === undefined) return null;
  const [read, write] = [formatRate(t.read_bps), formatRate(t.write_bps)];
  const waits = (t.io_full_avg10 ?? 0) >= WAITS_FROM && !causes<Rates>([...load.terms, ...load.others], disk, DISK_FROM).includes(t);
  const facts = [
    cores(t) < 0.05 ? "" : copy.cores(twoFigures(cores(t))),
    read === "" ? "" : `${copy.reads(false)} ${read}`,
    write === "" ? "" : `${copy.writes(false)} ${write}`,
    waits ? copy.waits : "",
  ].filter((f) => f !== "");
  return facts.length === 0 ? null : facts.join(" · ");
}

export interface HeldLoad {
  load: TermHostLoad | null;
  /** Epoch ms of the reading. */
  at: number;
}

/** What is shown after a reading at `at`: the one before when that is younger than a step and says the same of the machine. */
export function holdLoad(prev: HeldLoad | null, load: TermHostLoad | null, at: number): HeldLoad {
  if (prev === null || prev.load === null || load === null) return { load, at };
  const same = prev.load.io_busy === load.io_busy && prev.load.cpu_busy === load.cpu_busy;
  return same && at >= prev.at && at - prev.at < LOAD_STEP_MS ? prev : { load, at };
}
