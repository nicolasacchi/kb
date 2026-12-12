import { expect, type APIRequestContext, type Page } from "@playwright/test";
import { BASE } from "../helpers";

// PHUI2 unit 0b - seeded data for the phone specs. Everything is created through the public API at
// test time and removed in the owning file's afterAll. Frozen after the PH2-0B merge.
//
// Two groups:
//  - the W3 header-pill seed that spa-responsive.* has always used (one open comment + one anchor on
//    the canon kitchen-sink artifact), moved here so the split spec files share it;
//  - the probe seed (`seedPhone2`): extra comments, a parent session with a subagent child, a slate
//    with several post kinds, a reading list. Any part that cannot be seeded comes back `null` and the
//    probe reports null rows for the routes that need it (the PR body names which).

/** A canon root artifact that always exists in the e2e corpus (global-setup.ts). */
export const ARTIFACT = "/a/canon/kitchen-sink.html";

/** W3: the body of the one open comment that keeps the InboxPill condition live. */
export const SEED_BODY = "spa-responsive seed — keeps the inbox pill condition live";

export async function kitchenSinkId(request: APIRequestContext): Promise<string> {
  const r = await request.get(`${BASE}/api/kb/canon/docs?limit=20`);
  expect(r.status()).toBe(200);
  const docs = (await r.json()) as { id: string; path: string }[];
  const ks = docs.find((d) => d.path.endsWith("kitchen-sink.html"));
  expect(ks, "kitchen-sink.html indexed in the canon corpus").toBeTruthy();
  return ks!.id;
}

export async function expectNoHorizontalScroll(page: Page): Promise<void> {
  const { overflow, wide } = await page.evaluate(() => {
    const vw = window.innerWidth;
    const wide = Array.from(document.body.querySelectorAll<HTMLElement>("*"))
      .filter((el) => el.getBoundingClientRect().right > vw + 1)
      .slice(0, 6)
      .map((el) => `${el.tagName.toLowerCase()}.${String(el.className).slice(0, 40)}`);
    return { overflow: document.documentElement.scrollWidth - vw, wide };
  });
  expect(overflow, `page must not scroll horizontally (wide: ${wide.join(", ")})`).toBeLessThanOrEqual(1);
}

export type HeaderSeed = { artifactId: string; commentId: string };

/**
 * W3 - seeds ONE open comment + ONE corkboard anchor so the header-pill overflow condition is
 * DETERMINISTIC: without it, whether the InboxPill/AnchorPill render (and blow the fixed-height
 * no-wrap 390px header out sideways) depended on which earlier specs left open comments behind.
 * Call from beforeAll; pass the result to `unseedHeaderPills` in afterAll.
 */
export async function seedHeaderPills(request: APIRequestContext): Promise<HeaderSeed> {
  const artifactId = await kitchenSinkId(request);
  // One open comment -> InboxPill condition (fleet-wide totalOpen >= 1).
  const post = await request.post(`${BASE}/api/kb/canon/review/${artifactId}/comments`, {
    data: { body: SEED_BODY, author: "you", anchor: { kind: "file" } },
  });
  expect(post.status()).toBe(201);
  const comment = (await post.json()) as { id: string };
  // One corkboard pin -> AnchorPill condition (idempotent).
  const pin = await request.post(`${BASE}/api/kb/canon/anchors/${artifactId}`);
  expect(pin.ok()).toBe(true);
  return { artifactId, commentId: comment.id };
}

/** Resolve + unpin, so later specs see the state they saw before this file ran. */
export async function unseedHeaderPills(request: APIRequestContext, seeded: HeaderSeed | null): Promise<void> {
  if (!seeded) return;
  await request.post(`${BASE}/api/kb/canon/review/${seeded.artifactId}/comments/${seeded.commentId}/resolve`);
  await request.delete(`${BASE}/api/kb/canon/anchors/${seeded.artifactId}`);
}

// ---------------------------------------------------------------- probe seed

export type Phone2Seed = {
  artifactId: string | null;
  /** Open comments on the kitchen-sink artifact (they also make the inbox non-empty). */
  commentIds: string[];
  /** A parent session and its subagent child; null when the transcript POST was refused. */
  session: { parent: string; child: string; artifactIds: string[] } | null;
  /** A slate with several post kinds; null when the slate routes refused. */
  slate: { slug: string; kinds: string[] } | null;
  /** A reading list with entries (`/lists/<kb>/<id>`); null when it could not be created. */
  list: { kb: string; id: string } | null;
  /** What could not be seeded, for the PR body. */
  missing: string[];
};

const tag = Date.now().toString(36);

function transcript(sid: string, o: { prompt: string; closing: string; parent?: string; root?: string }): string {
  const lines: string[] = [];
  if (o.parent !== undefined) {
    lines.push(
      JSON.stringify({ type: "adapter-meta", harness: "claude", sessionId: sid, parentSessionId: o.parent, rootSessionId: o.root ?? o.parent }),
    );
  }
  lines.push(
    `{"type":"user","timestamp":"2026-07-01T09:00:00Z","cwd":"/proj/phone2","gitBranch":"main","promptSource":"typed","message":{"role":"user","content":${JSON.stringify(o.prompt)}}}`,
  );
  lines.push(
    `{"type":"assistant","timestamp":"2026-07-01T09:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":${JSON.stringify(o.closing)}}]}}`,
  );
  return `<pre>${lines.join("\n")}</pre>`;
}

async function seedSession(request: APIRequestContext, sid: string, o: { prompt: string; closing: string; parent?: string }): Promise<string | null> {
  const r = await request.post(`${BASE}/api/kb/mem/artifacts`, {
    data: {
      title: `Session transcript 20260701T0900${sid.slice(-4)}Z`,
      body_html: transcript(sid, o),
      category: "memory-session",
      session_id: sid,
    },
  });
  if (!r.ok()) return null;
  const j = (await r.json().catch(() => null)) as { id?: string } | null;
  return j?.id ?? null;
}

/** Poll /api/sessions until `sid` is listed with `children` subagent children (capture indexing is
 * asynchronous, and the list collapses a child under its root, so the CHILD is never listed itself). */
async function waitForSession(request: APIRequestContext, sid: string, children: number): Promise<boolean> {
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    const r = await request.get(`${BASE}/api/sessions`);
    if (r.ok()) {
      const b = (await r.json()) as { sessions?: { session_id: string; child_count?: number }[] };
      if (b.sessions?.some((s) => s.session_id === sid && (s.child_count ?? 0) >= children)) return true;
    }
    await new Promise((res) => setTimeout(res, 250));
  }
  return false;
}

// One session id per slate post: the daemon caps a session at six posts a minute.
let agentSeq = 0;
async function slatePost(request: APIRequestContext, slug: string, body: Record<string, unknown>): Promise<boolean> {
  agentSeq += 1;
  const r = await request.post(`${BASE}/api/slates/${slug}/posts`, {
    data: { prov: { harness: "codex", origin: "agent", session_id: `phone2-agent-${tag}-${agentSeq}` }, ...body },
    headers: { "Content-Type": "application/json" },
  });
  return r.status() < 300;
}

const PHONE2_COMMENT_PREFIX = "phone2 probe:";

/**
 * Remove every leftover `seedPhone2` set, whatever its tag. `seedPhone2`'s tag is per worker and
 * `cleanupPhone2` runs in the OWNING worker's `afterAll`; a worker that died (a failed test restarts
 * it) never cleans, and the next file then measures pages with one extra session, slate post and list
 * row. The e2e run has one worker, so at the start of a seed everything named `phone2-*` is stale.
 * Best effort per lane: a lane that cannot be read or deleted is skipped, never thrown.
 */
export async function cleanupStalePhone2(request: APIRequestContext): Promise<string[]> {
  const log: string[] = [];
  const del = async (url: string) => {
    const r = await request.delete(url);
    log.push(`DELETE ${url.replace(BASE, "")} -> ${r.status()}`);
  };
  const quiet = async (f: () => Promise<unknown>) => {
    try {
      await f();
    } catch {
      /* best effort */
    }
  };
  // Sessions: parents are listed (children collapse under them, so find those through the parent).
  await quiet(async () => {
    const r = await request.get(`${BASE}/api/sessions`);
    if (!r.ok()) return;
    const rows = ((await r.json()) as { sessions?: { session_id: string; kb?: string; artifact_id?: string }[] }).sessions ?? [];
    // A child whose parent is already gone is listed as a root: delete it by its own row.
    for (const row of rows.filter((x) => x.session_id.startsWith("phone2-child-") && x.artifact_id)) {
      await del(`${BASE}/api/kb/${row.kb ?? "mem"}/artifacts/${row.artifact_id}?purge=true`);
    }
    for (const row of rows.filter((x) => x.session_id.startsWith("phone2-parent-"))) {
      const kids = await request.get(`${BASE}/api/sessions/${encodeURIComponent(row.session_id)}/children`);
      if (kids.ok()) {
        const items = ((await kids.json()) as { items?: { session_id: string }[] }).items ?? [];
        for (const k of items.filter((c) => c.session_id.startsWith("phone2-child-"))) {
          const d = await request.get(`${BASE}/api/sessions/${encodeURIComponent(k.session_id)}`);
          if (!d.ok()) continue;
          const j = (await d.json()) as { artifact_id?: string; kb?: string };
          if (j.artifact_id) await del(`${BASE}/api/kb/${j.kb ?? row.kb ?? "mem"}/artifacts/${j.artifact_id}?purge=true`);
        }
      }
      if (row.artifact_id) await del(`${BASE}/api/kb/${row.kb ?? "mem"}/artifacts/${row.artifact_id}?purge=true`);
    }
  });
  // Deleting a session artifact reaches the list asynchronously: wait (bounded) until it is gone, so
  // a seed that follows cannot count a row that is already deleted.
  await quiet(async () => {
    const deadline = Date.now() + 15_000;
    while (Date.now() < deadline) {
      const r = await request.get(`${BASE}/api/sessions`);
      const rows = r.ok() ? ((await r.json()) as { sessions?: { session_id: string }[] }).sessions ?? [] : [];
      if (!rows.some((x) => x.session_id.startsWith("phone2-"))) return;
      await new Promise((res) => setTimeout(res, 250));
    }
  });
  // Slates.
  await quiet(async () => {
    const r = await request.get(`${BASE}/api/slates`);
    if (!r.ok()) return;
    const rows = (await r.json()) as { slug: string }[];
    for (const row of rows.filter((x) => x.slug.startsWith("phone2-probe-"))) {
      await del(`${BASE}/api/slates/${encodeURIComponent(row.slug)}?purge=true`);
    }
  });
  // Reading lists.
  await quiet(async () => {
    const r = await request.get(`${BASE}/api/lists?include_archived=true`);
    if (!r.ok()) return;
    const rows = ((await r.json()) as { lists?: { kb: string; id: string; title: string }[] }).lists ?? [];
    for (const row of rows.filter((x) => x.title.startsWith("phone2 probe list "))) {
      await del(`${BASE}/api/kb/${row.kb}/lists/${row.id}`);
    }
  });
  // Open probe comments on the kitchen-sink artifact (they inflate the inbox).
  await quiet(async () => {
    const id = await kitchenSinkId(request);
    const r = await request.get(`${BASE}/api/kb/canon/review/${id}`);
    if (!r.ok()) return;
    const comments = ((await r.json()) as { comments?: { id: string; body: string; status?: string }[] }).comments ?? [];
    for (const c of comments.filter((x) => x.body.startsWith(PHONE2_COMMENT_PREFIX) && x.status !== "resolved")) {
      await request.post(`${BASE}/api/kb/canon/review/${id}/comments/${c.id}/resolve`);
    }
  });
  return log;
}

export async function seedPhone2(request: APIRequestContext): Promise<Phone2Seed> {
  await cleanupStalePhone2(request);
  const seed: Phone2Seed = { artifactId: null, commentIds: [], session: null, slate: null, list: null, missing: [] };

  try {
    seed.artifactId = await kitchenSinkId(request);
    // Three open comments of different lengths (a short one, a wrapping one, a reply-less one).
    const bodies = [
      "phone2 probe: short",
      "phone2 probe: a longer comment body that wraps over several lines on a 390 px column so the thread card has a real height to measure",
      "phone2 probe: third",
    ];
    for (const body of bodies) {
      const r = await request.post(`${BASE}/api/kb/canon/review/${seed.artifactId}/comments`, {
        data: { body, author: "you", anchor: { kind: "file" } },
      });
      if (r.status() === 201) seed.commentIds.push(((await r.json()) as { id: string }).id);
    }
    if (seed.commentIds.length === 0) seed.missing.push("comments");
  } catch {
    seed.missing.push("comments");
  }

  try {
    const parent = `phone2-parent-${tag}`;
    const child = `phone2-child-${tag}`;
    const a = await seedSession(request, parent, { prompt: "phone2 parent session", closing: "Parent done." });
    const b = await seedSession(request, child, { prompt: "phone2 subagent session", closing: "Child done.", parent });
    if (a && b && (await waitForSession(request, parent, 1))) {
      seed.session = { parent, child, artifactIds: [a, b] };
    } else {
      seed.missing.push("subagent session");
      for (const id of [a, b]) if (id) await request.delete(`${BASE}/api/kb/mem/artifacts/${id}`).catch(() => undefined);
    }
  } catch {
    seed.missing.push("subagent session");
  }

  try {
    const slug = `phone2-probe-${tag}`;
    const posted: string[] = [];
    const kinds: [string, Record<string, unknown>][] = [
      ["now", { kind: "now", line: "phone2 probe board in flight", topic: "phone2" }],
      ["warn", { kind: "warn", line: "phone2 probe warning line" }],
      ["take", { kind: "take", line: "phone2 take", subject: "crates/kb-server/src/phone2.rs" }],
      ["hand", { kind: "hand", line: "phone2 handoff note", subject: "crates/kb-server/src/phone2.rs" }],
      ["ask", { kind: "ask", line: "phone2 probe question?" }],
      ["found", { kind: "found", line: "phone2 found a thing", refs: ["path:e2e/phone2.rs:1"], topic: "phone2" }],
      ["idea", { kind: "idea", line: "phone2 idea worth a look" }],
      ["tried", { kind: "tried", line: "phone2 tried and failed", failed: "dead end" }],
    ];
    for (const [k, body] of kinds) if (await slatePost(request, slug, body)) posted.push(k);
    if (posted.length > 0) seed.slate = { slug, kinds: posted };
    else seed.missing.push("slate");
  } catch {
    seed.missing.push("slate");
  }

  try {
    const created = await request.post(`${BASE}/api/kb/canon/lists`, { data: { title: `phone2 probe list ${tag}` } });
    if (created.status() === 201) {
      const id = ((await created.json()) as { id: string }).id;
      const docs = (await (await request.get(`${BASE}/api/kb/canon/docs?limit=6`)).json()) as { id: string }[];
      for (const d of docs.slice(0, 4)) await request.post(`${BASE}/api/kb/canon/lists/${id}/entries`, { data: { artifact_id: d.id } });
      seed.list = { kb: "canon", id };
    } else {
      seed.missing.push("list");
    }
  } catch {
    seed.missing.push("list");
  }

  return seed;
}

export async function cleanupPhone2(request: APIRequestContext, seed: Phone2Seed | null): Promise<void> {
  if (!seed) return;
  const quiet = (p: Promise<unknown>) => p.catch(() => undefined);
  if (seed.artifactId) {
    for (const id of seed.commentIds) {
      await quiet(request.post(`${BASE}/api/kb/canon/review/${seed.artifactId}/comments/${id}/resolve`));
    }
  }
  if (seed.session) {
    for (const id of seed.session.artifactIds) await quiet(request.delete(`${BASE}/api/kb/mem/artifacts/${id}`));
  }
  if (seed.slate) await quiet(request.delete(`${BASE}/api/slates/${seed.slate.slug}?purge=true`));
  if (seed.list) await quiet(request.delete(`${BASE}/api/kb/${seed.list.kb}/lists/${seed.list.id}`));
}
