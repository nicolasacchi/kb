// The Knowledge tab of a terminal, for the specs: a pretended kb that keeps what is written, and the ways through the
// tab. Every memory is synthetic.

import { expect, type Locator, type Page } from "@playwright/test";
import { BASE } from "../helpers";
import { SID, TERM_ID } from "./fake-tap.mjs";
import { answer } from "./files-tab";

const DAY = 86_400;

interface Verdict {
  verdict: string;
  project?: string;
  note?: string;
  by: string;
  at: number;
}
interface About {
  sentence: string;
  created_unix: number;
  reach: { every_project: boolean; projects: string[] };
  only_when_named?: boolean;
  pinned?: boolean;
  reports?: { comment_id: string; reason: string; by: string; at: number }[];
  verdicts?: Verdict[];
  replaced_by?: { kb: string; id: string; title: string; source_relative: string };
}
interface Mem {
  title: string;
  text: string;
  about: About;
}

export interface KnowledgeWorld {
  mems: Record<string, Mem>;
  /** What is put on the prompt. */
  pastes: { text: string; enter?: boolean }[];
  /** Method and path of every write, with its body. */
  writes: { what: string; body: Record<string, unknown> | null }[];
  /** The queries of the searches. */
  asked: URLSearchParams[];
}

/** `now`: unix seconds, the clock of the page. */
function synthetic(now: number, project: string): Record<string, Mem> {
  const reach = { every_project: false, projects: [project] };
  return {
    port: {
      title: "The tests use port 5433",
      text: "The test database listens on 5433, not on 5432.\nThe one on 5432 is real: a test must never touch it.",
      about: { sentence: "The test database listens on 5433, not on 5432.", created_unix: now - 21 * DAY, reach },
    },
    short: {
      title: "Short answers",
      text: "First the answer, then the reason.\nNo long lists.",
      about: { sentence: "First the answer, then the reason. No long lists.", created_unix: now - 40 * DAY, reach: { every_project: true, projects: [] }, pinned: true },
    },
    carrier: {
      title: "The carrier changes in January",
      text: "From 7 January the labels have another format.\nThe old one is good until the end of the month.",
      about: { sentence: "From 7 January the labels have another format.", created_unix: now - 15 * DAY, reach, reports: [{ comment_id: "r1", reason: "the date is 12 January", by: "claude", at: now - 4 * DAY }] },
    },
    orders: {
      title: "Double orders share a code",
      text: "The code of the basket is enough to know them.\nIt happens when Pay is pressed twice.",
      about: { sentence: "The code of the basket is enough to know them.", created_unix: now - 240, reach },
    },
  };
}

/** `over` changes what there is before the page asks. `project`: the one the terminal is in. */
export async function mockKnowledge(page: Page, now: number, over: (w: KnowledgeWorld) => void = () => {}, project = "webshop"): Promise<KnowledgeWorld> {
  const w: KnowledgeWorld = { mems: synthetic(now, project), pastes: [], writes: [], asked: [] };
  over(w);
  const rel = (id: string) => `m/${id}.html`;
  const kb = (name: string, memory_scope: string | null) => ({ name, path: `/x/${name}`, doc_count: 1, last_index_at: null, memory_scope, default_search_category: null, code_url: null, embedding_model: null, project_slugs: [] });
  await page.route(/\/api\/kbs(\?.*)?$/, (r) => r.fulfill(answer([kb("mem", "global"), kb(project, null)])));
  const given = (id: string, turn: number) => ({ kb: "mem", id, title: w.mems[id].title, source_relative: rel(id), turn_id: `t-${turn}`, recalled_at: now - 60 + turn, used: false, about: w.mems[id].about });
  await page.route(new RegExp(`/api/sessions/${SID}/recalls`), (r) => r.fulfill(answer({ recalls: [given("carrier", 1), given("port", 2), given("short", 2)] })));
  await page.route(new RegExp(`/api/sessions/${SID}/memories`), (r) =>
    r.fulfill(answer({ memories: [{ kb: "mem", id: "orders", title: w.mems.orders.title, path: "/x", source_relative: rel("orders"), mtime_unix: now - 240, kb_salience: 0.5, about: w.mems.orders.about }] })),
  );
  await page.route(/\/api\/memory\/recall/, (r) => {
    const q = new URL(r.request().url()).searchParams;
    w.asked.push(q);
    const words = (q.get("q") ?? "").toLowerCase();
    const hits = Object.entries(w.mems).filter(([, m]) => `${m.title} ${m.text}`.toLowerCase().includes(words));
    return r.fulfill(
      answer({ ms: 1, hits: hits.map(([id, m]) => ({ id, kb: "mem", title: m.title, path: "/p", source_relative: rel(id), summary: m.about.sentence, score: 1, salience: 1, pinned: m.about.pinned ?? false, global: false, linked_kbs: m.about.reach.projects, age_days: (now - m.about.created_unix) / DAY, verdicts: m.about.verdicts })) }),
    );
  });
  await page.route(/\/api\/memory\/verdicts/, (r) => {
    const memories = Object.entries(w.mems).flatMap(([id, m]) => (m.about.verdicts ?? []).filter((v) => v.verdict !== "useful").map((verdict) => ({ kb: "mem", id, title: m.title, source_relative: rel(id), verdict, about: m.about })));
    return r.fulfill(answer({ memories, total: memories.length }));
  });
  await page.route(/\/api\/kb\/mem\/(memories|artifacts)(\/|$|\?)/, (r) => {
    const req = r.request();
    const url = new URL(req.url());
    const method = req.method();
    const body = method === "GET" ? null : ((req.postDataJSON() as Record<string, unknown> | null) ?? null);
    if (method !== "GET") w.writes.push({ what: `${method} ${url.pathname}${url.search}`, body });
    const [, , , , kind, id, leaf] = url.pathname.split("/");
    if (kind === "artifacts") {
      if (method !== "POST") {
        delete w.mems[id];
        return r.fulfill(answer({ id }));
      }
      const old = typeof body?.supersedes === "string" ? w.mems[body.supersedes] : undefined;
      w.mems.fresh = { title: String(body?.title), text: String(body?.body), about: { sentence: String(body?.summary), created_unix: now, reach: old?.about.reach ?? { every_project: false, projects: [project] } } };
      if (old) old.about = { ...old.about, replaced_by: { kb: "mem", id: "fresh", title: w.mems.fresh.title, source_relative: rel("fresh") } };
      return r.fulfill(answer({ id: "fresh", path: rel("fresh") }, 201));
    }
    const m = w.mems[id];
    if (m === undefined) return r.fulfill(answer({ detail: "no such memory" }, 404));
    if (leaf === undefined) return r.fulfill(answer({ kb: "mem", id, title: m.title, source_relative: rel(id), text: m.text, about: m.about }));
    if (leaf === "replaces") {
      for (const o of Object.values(w.mems)) if (o.about.replaced_by?.id === id) o.about = { ...o.about, replaced_by: undefined };
      delete w.mems[id];
      return r.fulfill(answer({ id }));
    }
    const verdict = String(body?.verdict ?? url.searchParams.get("verdict"));
    const where = (body?.project ?? url.searchParams.get("project") ?? undefined) as string | undefined;
    const was = (m.about.verdicts ?? []).find((v) => v.verdict === verdict && v.project === where);
    const rest = (m.about.verdicts ?? []).filter((v) => v !== was);
    m.about = { ...m.about, verdicts: method === "PUT" ? [...rest, { verdict, project: where, note: (body?.note as string | undefined) ?? was?.note, by: "you", at: now }] : rest };
    return r.fulfill(answer({ verdicts: m.about.verdicts }));
  });
  return w;
}

/** What is put on the prompt is kept in `w`. */
export async function mockPrompt(page: Page, w: KnowledgeWorld): Promise<void> {
  await page.route(`**/api/terms/${TERM_ID}/paste`, (r) => {
    w.pastes.push(r.request().postDataJSON() as { text: string; enter?: boolean });
    return r.fulfill(answer({}));
  });
}

export const knowledge = (page: Page): Locator => page.locator('[data-testid="knowledge-rail"]');
/** The row of a memory; one behind the field or the form is not on the page. */
export const memoryRow = (page: Page, id: string): Locator => page.locator(`[data-key="mem/${id}"]:visible`);
export const act = (row: Locator, name: string): Locator => row.locator(`[data-act="${name}"]`);

export async function openKnowledge(page: Page, phone: boolean): Promise<void> {
  await page.goto(`${BASE}/term/${TERM_ID}`);
  if (phone) await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
  await page.locator('[data-testid="term-tab-knowledge"]').click({ timeout: 20_000 });
  await expect(knowledge(page)).toBeVisible({ timeout: 15_000 });
}

export async function openMemory(page: Page, id: string): Promise<Locator> {
  const row = memoryRow(page, id);
  await act(row, "open").click({ timeout: 20_000 });
  await expect(act(row, "useful")).toBeVisible();
  return row;
}
